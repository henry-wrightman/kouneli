//! The simulator backend (decision register D29, D37): real `ami-node`
//! engines behind the section 12 API, joined by simulated links and driven
//! by simulated time.

use core::fmt;
use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ami_core::{Ami, Aspect, Backend as _, Destination, InboundConfig, Inboxes};
use ami_node::{
    Engine, IdentityKeys, Millis, NodeBackend, NodeError, RouterConfig, SECRET_KEY_LEN,
};
use ami_types::InterfaceId;

use crate::{ConfigError, Link, LinkConfig, SimClock, SimInstant, SimRng};

/// The backend each simulated node runs: the real engine, reading the
/// simulation's clock.
pub type SimBackend = NodeBackend<Box<dyn Fn() -> Millis + Send + Sync>>;

/// The bitrate a simulated interface tells routing, for its announce budget.
const BITRATE_BPS: u64 = 10_000_000;
/// The bitrate a simulated LoRa interface tells routing (*provisional*).
const LORA_BITRATE_BPS: u64 = 5_000;
/// How long [`SimNet::settle`] may run before it gives up.
const SETTLE_MAX: Duration = Duration::from_secs(600);

/// One node in a [`SimNet`]. Cheap to clone.
#[derive(Clone, Debug)]
pub struct SimNode {
    index: usize,
    network: Arc<Ami<SimBackend>>,
}

impl SimNode {
    /// The node's section 12 API.
    #[must_use]
    pub fn network(&self) -> &Ami<SimBackend> {
        &self.network
    }

    /// The node's destination for `aspect`, which it starts accepting and
    /// announcing.
    pub fn register(&self, aspect: &Aspect) -> Destination {
        self.network.backend().register(aspect)
    }
}

/// Why a connection couldn't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectError {
    /// The link settings were out of range.
    Config(ConfigError),
    /// A node's routing has no room for another interface.
    NoRoom,
    /// A node belongs to another simulation, or is the same node twice.
    Nodes,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "link settings: {error}"),
            Self::NoRoom => f.write_str("a node has no room for another interface"),
            Self::Nodes => f.write_str("those nodes can't be connected"),
        }
    }
}

/// One direction of a connection.
#[derive(Debug)]
struct Wire {
    from: usize,
    from_interface: InterfaceId,
    to: usize,
    to_interface: InterfaceId,
    link: Link,
}

/// Nodes, the links between them, and the clock they share.
#[derive(Debug)]
pub struct SimNet {
    clock: SimClock,
    millis: Arc<AtomicU64>,
    rng: SimRng,
    nodes: Vec<SimNode>,
    interfaces: Vec<u32>,
    wires: Vec<Wire>,
    dropped: u64,
}

impl SimNet {
    /// An empty network whose identities, losses and jitter all come from
    /// `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            clock: SimClock::new(),
            millis: Arc::new(AtomicU64::new(0)),
            rng: SimRng::new(seed),
            nodes: Vec::new(),
            interfaces: Vec::new(),
            wires: Vec::new(),
            dropped: 0,
        }
    }

    /// Adds a node with an identity drawn from the seed and inbound streams
    /// sized by `inbound`.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    pub fn add_node(&mut self, inbound: InboundConfig) -> Result<SimNode, NodeError> {
        let mut secret = ami_node::Zeroizing::new([0_u8; SECRET_KEY_LEN]);
        for chunk in secret.chunks_mut(8) {
            let word = self.rng.next_u64().to_le_bytes();
            chunk.copy_from_slice(word.get(..chunk.len()).unwrap_or(&word));
        }
        let keys = IdentityKeys::from_secret_bytes(&secret);
        let inboxes = Inboxes::new(inbound);
        let engine = Engine::new(keys, RouterConfig::default(), inboxes.clone())?;
        let millis = Arc::clone(&self.millis);
        let clock: Box<dyn Fn() -> Millis + Send + Sync> =
            Box::new(move || Millis(millis.load(Ordering::Acquire)));
        let node = SimNode {
            index: self.nodes.len(),
            network: Arc::new(Ami::new(NodeBackend::new(engine, clock), inboxes)),
        };
        self.nodes.push(node.clone());
        self.interfaces.push(0);
        Ok(node)
    }

    /// Connects `a` and `b` with a link each way, both with `config`. Each
    /// node gets a point-to-point interface and announces on it.
    ///
    /// # Errors
    ///
    /// A [`ConnectError`] if the settings are out of range, a node has no
    /// room for another interface, or the nodes can't be connected.
    pub fn connect(
        &mut self,
        a: &SimNode,
        b: &SimNode,
        config: LinkConfig,
    ) -> Result<(), ConnectError> {
        if a.index == b.index || !self.owns(a) || !self.owns(b) {
            return Err(ConnectError::Nodes);
        }
        let there = Link::new(config, self.rng.fork()).map_err(ConnectError::Config)?;
        let back = Link::new(config, self.rng.fork()).map_err(ConnectError::Config)?;
        let bitrate = if config.lora.is_some() {
            LORA_BITRATE_BPS
        } else {
            BITRATE_BPS
        };
        let on_a = self.open(a, bitrate)?;
        let on_b = self.open(b, bitrate)?;
        self.wires.push(Wire {
            from: a.index,
            from_interface: on_a,
            to: b.index,
            to_interface: on_b,
            link: there,
        });
        self.wires.push(Wire {
            from: b.index,
            from_interface: on_b,
            to: a.index,
            to_interface: on_a,
            link: back,
        });
        Ok(())
    }

    /// Simulated time since the network was made.
    #[must_use]
    pub fn now(&self) -> Duration {
        self.clock.now().since_start()
    }

    /// Frames refused by a link: too large, its queue full, or no link for
    /// the interface.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Runs until no node has a frame waiting and no frame is in flight, or
    /// ten simulated minutes pass. On a lossless network every send has then
    /// been delivered or dropped.
    pub fn settle(&mut self) {
        let deadline = self.clock.now().checked_add(SETTLE_MAX);
        loop {
            while self.step() {}
            let in_flight = self.wires.iter().any(|wire| wire.link.in_flight() > 0);
            let next = self
                .wires
                .iter()
                .filter_map(|wire| wire.link.next_delivery_at())
                .min();
            match next {
                Some(at) if in_flight && deadline.is_none_or(|end| at <= end) => {
                    self.advance_to(at)
                }
                _ => return,
            }
        }
    }

    /// Runs for `duration` of simulated time: deliveries, retries and every
    /// other timer that falls due.
    pub fn run_for(&mut self, duration: Duration) {
        let Some(end) = self.clock.now().checked_add(duration) else {
            return;
        };
        loop {
            while self.step() {}
            match self.next_event() {
                Some(at) if at <= end => self.advance_to(at),
                _ => {
                    self.advance_to(end);
                    while self.step() {}
                    return;
                }
            }
        }
    }

    fn owns(&self, node: &SimNode) -> bool {
        self.nodes
            .get(node.index)
            .is_some_and(|ours| Arc::ptr_eq(&ours.network, &node.network))
    }

    /// Opens a fresh interface on `node`.
    fn open(&mut self, node: &SimNode, bitrate: u64) -> Result<InterfaceId, ConnectError> {
        let count = self
            .interfaces
            .get_mut(node.index)
            .ok_or(ConnectError::Nodes)?;
        *count = count.saturating_add(1);
        let interface = InterfaceId::new(*count);
        let now = self.engine_now();
        let opened = node
            .network
            .backend()
            .engine()
            .open_interface(interface, bitrate, false, now);
        if opened {
            Ok(interface)
        } else {
            Err(ConnectError::NoRoom)
        }
    }

    fn engine_now(&self) -> Millis {
        Millis(self.millis.load(Ordering::Acquire))
    }

    fn advance_to(&mut self, at: SimInstant) {
        if self.clock.advance_to(at).is_ok() {
            let ms = u64::try_from(self.clock.now().since_start().as_millis()).unwrap_or(u64::MAX);
            self.millis.store(ms, Ordering::Release);
        }
    }

    /// The next delivery or node timer.
    fn next_event(&self) -> Option<SimInstant> {
        let deliveries = self
            .wires
            .iter()
            .filter_map(|wire| wire.link.next_delivery_at());
        let timers = self.nodes.iter().filter_map(|node| {
            let wake = node.network.backend().engine().next_wake();
            SimInstant::from_start(Duration::ZERO).checked_add(Duration::from_millis(wake.0))
        });
        deliveries
            .chain(timers)
            .filter(|at| *at >= self.clock.now())
            .min()
    }

    /// Does everything due now: timers, frames out, deliveries in. True if
    /// anything moved.
    fn step(&mut self) -> bool {
        let now = self.engine_now();
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            if now >= engine.next_wake() {
                engine.tick(now);
            }
        }
        let sent = self.send_frames(now);
        let delivered = self.deliver(now);
        sent || delivered
    }

    fn send_frames(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = false;
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            while let Some((interface, frame)) = engine.next_frame(now) {
                moved = true;
                let wire = self
                    .wires
                    .iter_mut()
                    .find(|wire| wire.from == node.index && wire.from_interface == interface);
                if !wire.is_some_and(|wire| wire.link.send(at, frame).is_ok()) {
                    self.dropped = self.dropped.saturating_add(1);
                }
            }
        }
        moved
    }

    fn deliver(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = false;
        for wire in &mut self.wires {
            while let Ok(Some(delivery)) = wire.link.poll(at) {
                moved = true;
                if let Some(node) = self.nodes.get(wire.to) {
                    let mut engine = node.network.backend().engine();
                    engine.receive(wire.to_interface, &delivery.frame, now);
                }
            }
        }
        moved
    }
}
