//! The browser node on the page's event loop (ADR 0014 decision 5): its
//! clock and timers, its WebSocket, its kept identity, and the task that
//! drives the engine.

mod kept;
mod lock;
#[cfg(any(test, feature = "pipe"))]
mod pipe;
mod socket;
mod store;
mod time;

use std::cell::{Cell, RefCell};
use std::fmt;
use std::future::poll_fn;
use std::rc::Rc;
use std::sync::Arc;

use kouneli_core::{Aspect, Backend as _, Destination, InboundConfig, Inboxes, Kouneli};
use kouneli_node::{Engine, IdentityKeys, Millis, NodeBackend, RouterConfig};
use kouneli_types::InterfaceId;

use crate::BrowserNetwork;
use crate::drive::{Connection, ConnectionState, Counts, Driver};
use crate::handle::Backend;
use crate::signal::Signal;

/// Why a browser node couldn't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StartError {
    /// The page has no `performance` clock or no `setTimeout`.
    NoClock,
    /// The page's `crypto.getRandomValues` couldn't make keys.
    Random,
    /// The routing settings were out of range.
    Config,
    /// A kept identity's name is empty, longer than [`crate::NAME_MAX`]
    /// bytes, or has a control character.
    Name,
    /// The page has no IndexedDB or no Web Locks, as in Node.
    NoStorage,
    /// Another tab or worker runs the kept identity, and the caller
    /// wouldn't wait.
    Held,
    /// IndexedDB or the Web Lock failed.
    Storage,
    /// What is stored for the identity isn't keys or an emission time. It
    /// is left as it is.
    Malformed,
}

/// Why a connection to a gateway couldn't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectError {
    /// The browser refused the URL: not a `ws:` or `wss:` URL, or `ws:`
    /// from a page served over HTTPS.
    Url,
    /// The node has stopped.
    Stopped,
    /// Every interface ID has been used.
    NoIds,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoClock => "the page has no performance clock or timers",
            Self::Random => "the page couldn't give randomness for keys",
            Self::Config => "the routing settings are out of range",
            Self::Name => "the identity's name is empty, too long or has a control character",
            Self::NoStorage => "the page has no IndexedDB or no Web Locks",
            Self::Held => "another tab or worker runs the identity",
            Self::Storage => "the browser's storage or its Web Lock failed",
            Self::Malformed => "what is stored for the identity isn't keys or a time",
        })
    }
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Url => "the browser refused the gateway's URL",
            Self::Stopped => "the node has stopped",
            Self::NoIds => "every interface ID has been used",
        })
    }
}

impl std::error::Error for StartError {}
impl std::error::Error for ConnectError {}

/// What the node and its driving task share.
struct Inner {
    network: Arc<Kouneli<Backend>>,
    signal: Arc<Signal>,
    timer: time::Timer,
    driver: RefCell<Driver>,
    stopped: Cell<bool>,
    last_id: Cell<u32>,
    /// The kept identity's storage and lock, if it is one.
    kept: Option<kept::Kept>,
}

impl Inner {
    fn with_driver<R>(&self, f: impl FnOnce(&mut Driver) -> R) -> Option<R> {
        self.driver.try_borrow_mut().ok().map(|mut d| f(&mut d))
    }
}

/// A node running in the page, with an identity for this page load.
/// Dropping it shuts it down.
pub struct BrowserNode {
    inner: Rc<Inner>,
}

impl fmt::Debug for BrowserNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserNode")
            .field("stopped", &self.inner.stopped.get())
            .finish_non_exhaustive()
    }
}

impl BrowserNode {
    /// Starts a node with new keys, delivering into streams sized by
    /// `inbound`, on the page's event loop. It connects to nothing until
    /// [`BrowserNode::connect`].
    ///
    /// # Errors
    ///
    /// [`StartError`] if the page lacks a clock, timers or randomness.
    pub fn start(inbound: InboundConfig) -> Result<Self, StartError> {
        if !time::available() {
            return Err(StartError::NoClock);
        }
        let keys = IdentityKeys::generate().map_err(|_| StartError::Random)?;
        Self::launch(keys, inbound, None)
    }

    /// Starts a node as the identity kept under `name` in the origin's
    /// IndexedDB, making it the first time, as [`BrowserNode::start`] does
    /// otherwise. It holds a Web Lock on the identity while it runs; with
    /// `wait`, this waits for another tab or worker to let go of it. Each
    /// announce waits until its emission time is stored, as spec §8 asks.
    ///
    /// The keys are readable by any script on the origin: see ADR 0014.
    /// The node asks the browser to keep the origin's storage; see
    /// [`BrowserNode::storage_persisted`].
    ///
    /// # Errors
    ///
    /// [`StartError`] if the page lacks a clock, IndexedDB or Web Locks;
    /// if the identity is held and `wait` is false; or if storage fails or
    /// holds something else.
    pub async fn start_kept(
        name: &str,
        wait: bool,
        inbound: InboundConfig,
    ) -> Result<Self, StartError> {
        if !time::available() {
            return Err(StartError::NoClock);
        }
        let (kept, keys, stored) = kept::open(name, wait).await?;
        Self::launch(keys, inbound, Some((kept, stored)))
    }

    fn launch(
        keys: IdentityKeys,
        inbound: InboundConfig,
        kept: Option<(kept::Kept, u64)>,
    ) -> Result<Self, StartError> {
        let inboxes = Inboxes::new(inbound);
        // A browser is an end node: it doesn't relay (ADR 0014).
        let mut engine = Engine::new(keys, RouterConfig::default(), inboxes.clone())
            .map_err(|_| StartError::Config)?;
        if let Some(unix) = time::unix_now() {
            engine.set_unix_time(time::now(), unix);
        }
        let kept = kept.map(|(kept, stored)| {
            engine.keep_emission_times(stored);
            kept
        });
        let signal = Arc::new(Signal::default());
        let raise = Arc::clone(&signal);
        let clock: fn() -> Millis = time::now;
        let backend = NodeBackend::new(engine, clock).with_notify(move || raise.raise());
        let inner = Rc::new(Inner {
            network: Arc::new(Kouneli::new(backend, inboxes)),
            timer: time::Timer::new(&signal),
            signal,
            driver: RefCell::new(Driver::default()),
            stopped: Cell::new(false),
            last_id: Cell::new(0),
            kept,
        });
        wasm_bindgen_futures::spawn_local(run(Rc::clone(&inner)));
        Ok(Self { inner })
    }

    /// The section 12 API.
    #[must_use]
    pub fn network(&self) -> BrowserNetwork {
        BrowserNetwork(Arc::clone(&self.inner.network))
    }

    /// The node's destination for `aspect`, which it starts accepting and
    /// announcing. Subscribe to the aspect first so nothing is missed.
    pub fn register(&self, aspect: &Aspect) -> Destination {
        self.inner.network.backend().register(aspect)
    }

    /// Connects to the gateway at `url`, a `ws:` or `wss:` URL. Once it
    /// opens, it replaces any connection open, and the node announces
    /// itself on it; if it fails, the open one stays. A connection that
    /// closes isn't made again: watch [`BrowserNode::connection`] and call
    /// this again.
    ///
    /// # Errors
    ///
    /// [`ConnectError`] if the browser refuses the URL or the node stopped.
    pub fn connect(&self, url: &str) -> Result<(), ConnectError> {
        self.attach(|id, signal| {
            let socket = socket::Socket::open(url, id, signal).map_err(|_| ConnectError::Url)?;
            Ok(Box::new(socket))
        })
    }

    /// Where the connection to a gateway stands.
    #[must_use]
    pub fn connection(&self) -> ConnectionState {
        self.inner
            .with_driver(|d| d.state())
            .unwrap_or(ConnectionState::None)
    }

    /// Whether a connection to a gateway is open.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connection() == ConnectionState::Open
    }

    /// Whether the node has a path to `to` now, for pages and tests that
    /// wait for an announce.
    #[must_use]
    pub fn knows_path(&self, to: &Destination) -> bool {
        let engine = self.inner.network.backend().engine();
        engine.knows_path(to, time::now())
    }

    /// Frames handed to connections, and packets taken from them.
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        let counts = self.counts();
        (counts.sent, counts.received)
    }

    /// Frames a connection couldn't take; connections that closed before
    /// they opened; and connections routing had no room for.
    #[must_use]
    pub fn connection_losses(&self) -> (u64, u64, u64) {
        let counts = self.counts();
        (counts.dropped, counts.failed, counts.refused)
    }

    /// Packets dropped as they arrived because the node hadn't taken the
    /// ones before.
    #[must_use]
    pub fn packets_dropped(&self) -> u64 {
        self.inner.with_driver(|d| d.overflowed()).unwrap_or(0)
    }

    /// Emission times a kept identity couldn't store. Announces wait while
    /// one is failing.
    #[must_use]
    pub fn emission_writes_failed(&self) -> u64 {
        self.inner.kept.as_ref().map_or(0, kept::Kept::failures)
    }

    /// Whether the browser keeps the origin's storage until the user clears
    /// it, for a kept identity once the browser has answered. Without it
    /// the browser may clear it, and the identity with it.
    #[must_use]
    pub fn storage_persisted(&self) -> Option<bool> {
        self.inner.kept.as_ref().and_then(kept::Kept::persisted)
    }

    /// Whether the node has stopped.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.inner.stopped.get()
    }

    /// Stops the node: sends are refused, streams yield what they hold and
    /// end, receipts still waiting are unconfirmed, and the connection
    /// closes.
    pub fn shutdown(&self) {
        self.inner.stopped.set(true);
        self.inner.network.close();
        self.inner.signal.raise();
    }

    fn counts(&self) -> Counts {
        self.inner.with_driver(|d| d.counts()).unwrap_or_default()
    }

    /// Hands the driver the connection `make` opens, with a fresh ID.
    fn attach(
        &self,
        make: impl FnOnce(InterfaceId, &Arc<Signal>) -> Result<Box<dyn Connection>, ConnectError>,
    ) -> Result<(), ConnectError> {
        if self.is_stopped() {
            return Err(ConnectError::Stopped);
        }
        let id = self
            .inner
            .last_id
            .get()
            .checked_add(1)
            .ok_or(ConnectError::NoIds)?;
        let connection = make(InterfaceId::new(id), &self.inner.signal)?;
        self.inner.last_id.set(id);
        self.inner
            .with_driver(|d| d.connect(connection))
            .ok_or(ConnectError::Stopped)?;
        self.inner.signal.raise();
        Ok(())
    }
}

impl Drop for BrowserNode {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Drives the engine until the node stops, then closes its connection.
async fn run(inner: Rc<Inner>) {
    while !inner.stopped.get() {
        let wait = step(&inner);
        inner.timer.arm(wait);
        poll_fn(|cx| inner.signal.poll_raised(cx)).await;
    }
    // A stopped node holds no timer, so a page or a Node script can end.
    inner.timer.clear();
    let mut engine = inner.network.backend().engine();
    let _ = inner.with_driver(|d| d.stop(&mut engine));
    if let Some(kept) = &inner.kept {
        kept.release();
    }
}

fn step(inner: &Rc<Inner>) -> Millis {
    let mut engine = inner.network.backend().engine();
    let now = time::now();
    let unix = time::unix_now();
    let wait = inner
        .with_driver(|d| d.step(&mut engine, now, unix))
        .unwrap_or(Millis(0));
    // Frames wait in the engine until it is stored (spec §8, D58).
    kept::store_due(inner, &engine, now);
    wait
}

#[cfg(test)]
mod tests;
