//! The gateway's listener (spec §7, ADR 0014, D115): it binds only the
//! address given (D12) and holds a bounded number of connections, each
//! handed over as an interface as soon as it's accepted.
//!
//! There is no per-address limit, as TCP listeners have: behind the proxy
//! that terminates TLS, every connection comes from the proxy (ADR 0014).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kouneli_iface::Interface;
use kouneli_types::InterfaceId;
use tokio::net::TcpListener;

use crate::{Origins, connection};

/// The most connections a gateway may hold, keeping the rest of the node's
/// interfaces for its peers and radios (ADR 0014).
pub const CONNECTIONS_MAX: usize = 32;

/// Gateway settings. All *provisional*, as ADR 0014 gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WsConfig {
    /// How long a connection may take to send its upgrade request.
    pub handshake_timeout: Duration,
    /// How long a connection may go without a valid frame, a pong included.
    pub idle: Duration,
    /// How often the gateway pings, under common proxies' 60 s read timeout.
    pub ping_every: Duration,
    /// How long one write may wait for the browser to read.
    pub write_timeout: Duration,
    /// Connections held at once, at most [`CONNECTIONS_MAX`].
    pub max_connections: usize,
}

impl Default for WsConfig {
    fn default() -> Self {
        Self {
            handshake_timeout: Duration::from_secs(10),
            idle: Duration::from_secs(600),
            ping_every: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
            max_connections: 16,
        }
    }
}

/// Listens on `addr`, the address configured (D12), for browsers whose
/// pages `origins` allows. A `max_connections` over [`CONNECTIONS_MAX`] is
/// held to it.
///
/// # Errors
///
/// Whatever binding returns.
pub async fn listen_ws(
    addr: SocketAddr,
    origins: Origins,
    config: WsConfig,
) -> io::Result<WsAcceptor> {
    Ok(WsAcceptor {
        listener: TcpListener::bind(addr).await?,
        origins: Arc::new(origins),
        config,
        slots: Slots::new(config.max_connections),
    })
}

/// Accepts browsers' connections within [`WsConfig::max_connections`].
#[derive(Debug)]
pub struct WsAcceptor {
    listener: TcpListener,
    origins: Arc<Origins>,
    config: WsConfig,
    slots: Slots,
}

impl WsAcceptor {
    /// The address listened on.
    ///
    /// # Errors
    ///
    /// Whatever the socket returns.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Waits for the next connection there is room for and returns it as
    /// interface `id`, before its handshake: it carries packets once the
    /// browser has upgraded, and closes if it doesn't within
    /// [`WsConfig::handshake_timeout`]. Connections past the cap are closed
    /// at once.
    ///
    /// Spawns the connection's tasks on the caller's Tokio runtime, and
    /// panics outside one, as Tokio does.
    ///
    /// # Errors
    ///
    /// Any accept error, such as running out of file descriptors. The
    /// caller waits a moment and accepts again.
    pub async fn accept(&self, id: InterfaceId) -> io::Result<Interface> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            let Some(slot) = self.slots.reserve() else {
                drop(stream);
                continue;
            };
            let origins = Arc::clone(&self.origins);
            return Ok(connection::start(id, stream, origins, self.config, slot));
        }
    }
}

/// The connections held, at most a number.
#[derive(Debug)]
struct Slots {
    held: Arc<AtomicUsize>,
    max: usize,
}

/// One connection's place, given back when dropped.
#[derive(Debug)]
pub(crate) struct Slot(Arc<AtomicUsize>);

impl Slots {
    fn new(max: usize) -> Self {
        Self {
            held: Arc::new(AtomicUsize::new(0)),
            max: max.min(CONNECTIONS_MAX),
        }
    }

    /// A place for one more connection, if there is room. Checking and
    /// counting is one step, so concurrent accepts can't pass the cap.
    fn reserve(&self) -> Option<Slot> {
        let room = |held: usize| (held < self.max).then(|| held.saturating_add(1));
        let held = self
            .held
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, room);
        held.ok().map(|_| Slot(Arc::clone(&self.held)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let less = |held: usize| Some(held.saturating_sub(1));
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, less);
    }
}

#[cfg(test)]
mod tests {
    use super::{CONNECTIONS_MAX, Slots};

    #[test]
    fn res_1_slots_stay_within_the_cap_and_come_back() {
        let slots = Slots::new(2);
        let first = slots.reserve().unwrap();
        let _second = slots.reserve().unwrap();
        assert!(slots.reserve().is_none());
        drop(first);
        assert!(slots.reserve().is_some());
    }

    #[test]
    fn res_1_a_cap_over_the_most_is_held_to_it() {
        let slots = Slots::new(CONNECTIONS_MAX + 10);
        let held: Vec<_> = (0..CONNECTIONS_MAX)
            .map(|_| slots.reserve().unwrap())
            .collect();
        assert!(slots.reserve().is_none());
        assert_eq!(held.len(), CONNECTIONS_MAX);
    }
}
