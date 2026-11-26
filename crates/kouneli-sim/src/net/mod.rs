//! The simulator backend (decision register D29, D37): real `kouneli-node`
//! engines behind the section 12 API, joined by simulated links and driven
//! by simulated time.

use core::fmt;
use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kouneli_core::{Aspect, Backend as _, Destination, InboundConfig, Inboxes, Kouneli};
use kouneli_node::{
    Engine, IdentityKeys, Millis, NodeBackend, NodeError, RouterConfig, SECRET_KEY_LEN,
};
use kouneli_types::InterfaceId;

mod lora;
mod run;

pub use lora::{AirId, MAX_AIRS};

use kouneli_types::limits::MTU;

use crate::{ConfigError, Link, LinkConfig, LinkStats, SimClock, SimInstant, SimRng};

/// The backend each simulated node runs: the real engine, reading the
/// simulation's clock.
pub type SimBackend = NodeBackend<Box<dyn Fn() -> Millis + Send + Sync>>;

/// The bitrate a simulated interface tells routing, for its announce budget.
const BITRATE_BPS: u64 = 10_000_000;
/// How long [`SimNet::settle`] may run before it gives up.
const SETTLE_MAX: Duration = Duration::from_secs(600);

/// One node in a [`SimNet`]. Cheap to clone.
#[derive(Clone, Debug)]
pub struct SimNode {
    index: usize,
    network: Arc<Kouneli<SimBackend>>,
}

impl SimNode {
    /// The node's section 12 API.
    #[must_use]
    pub fn network(&self) -> &Kouneli<SimBackend> {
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
    /// The link carries frames of at most `max` bytes, less than a packet
    /// (MTU). LoRa needs RNode's split frames, which come with RNode (D37).
    FrameLimit {
        /// The largest frame the link carries.
        max: usize,
    },
    /// A node belongs to another simulation, or is the same node twice.
    Nodes,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "link settings: {error}"),
            Self::NoRoom => f.write_str("a node has no room for another interface"),
            Self::FrameLimit { max } => {
                write!(f, "frames of at most {max} bytes can't carry a packet")
            }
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
    /// Frames the link holds at most; frames wait in the engine beyond it.
    capacity: usize,
    /// Whether frames get through: a node out of range loses them.
    reaches: bool,
}

/// The largest frame `config` carries: its limit, and a LoRa radio's.
fn carried(config: &LinkConfig) -> usize {
    match config.lora {
        Some(_) => config.max_frame_bytes.min(crate::MAX_LORA_PAYLOAD),
        None => config.max_frame_bytes,
    }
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
    airs: Vec<lora::Shared>,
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
            airs: Vec::new(),
        }
    }

    /// Adds a node with an identity drawn from the seed and inbound streams
    /// sized by `inbound`.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    pub fn add_node(&mut self, inbound: InboundConfig) -> Result<SimNode, NodeError> {
        self.add(inbound, false)
    }

    /// Adds a transport node (D39): one that relays announces and forwards
    /// single packets for others, with its identity hash as its transport ID.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    pub fn add_transport_node(&mut self, inbound: InboundConfig) -> Result<SimNode, NodeError> {
        self.add(inbound, true)
    }

    fn add(&mut self, inbound: InboundConfig, transport: bool) -> Result<SimNode, NodeError> {
        let mut secret = kouneli_node::Zeroizing::new([0_u8; SECRET_KEY_LEN]);
        for chunk in secret.chunks_mut(8) {
            let word = self.rng.next_u64().to_le_bytes();
            chunk.copy_from_slice(word.get(..chunk.len()).unwrap_or(&word));
        }
        let keys = IdentityKeys::from_secret_bytes(&secret);
        let inboxes = Inboxes::new(inbound);
        let router = RouterConfig {
            transport: transport.then(|| *keys.public().hash().as_bytes()),
            ..RouterConfig::default()
        };
        let engine = Engine::new(keys, router, inboxes.clone())?;
        let millis = Arc::clone(&self.millis);
        let clock: Box<dyn Fn() -> Millis + Send + Sync> =
            Box::new(move || Millis(millis.load(Ordering::Acquire)));
        let node = SimNode {
            index: self.nodes.len(),
            network: Arc::new(Kouneli::new(NodeBackend::new(engine, clock), inboxes)),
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
        let max = carried(&config);
        if max < MTU {
            return Err(ConnectError::FrameLimit { max });
        }
        let there = Link::new(config, self.rng.fork()).map_err(ConnectError::Config)?;
        let back = Link::new(config, self.rng.fork()).map_err(ConnectError::Config)?;
        let on_a = self.open(a, BITRATE_BPS, false)?;
        let on_b = match self.open(b, BITRATE_BPS, false) {
            Ok(interface) => interface,
            Err(error) => {
                a.network.backend().engine().close_interface(on_a);
                return Err(error);
            }
        };
        let capacity = config.capacity;
        self.wires.push(Wire {
            from: a.index,
            from_interface: on_a,
            to: b.index,
            to_interface: on_b,
            link: there,
            capacity,
            reaches: true,
        });
        self.wires.push(Wire {
            from: b.index,
            from_interface: on_b,
            to: a.index,
            to_interface: on_a,
            link: back,
            capacity,
            reaches: true,
        });
        Ok(())
    }

    /// Takes `to` out of `from`'s range, or brings it back: frames from
    /// `from` to `to` are lost in flight while out of range, as over a
    /// radio, and both interfaces stay open. One way only; call it twice
    /// for both. Returns false if the nodes aren't connected.
    pub fn set_in_range(&mut self, from: &SimNode, to: &SimNode, in_range: bool) -> bool {
        if !self.owns(from) || !self.owns(to) {
            return false;
        }
        let mut found = false;
        for wire in &mut self.wires {
            if wire.from == from.index && wire.to == to.index {
                wire.reaches = in_range;
                found = true;
            }
        }
        found
    }

    /// Simulated time since the network was made.
    #[must_use]
    pub fn now(&self) -> Duration {
        self.clock.now().since_start()
    }

    /// Runs until no frame or relayed announce is waiting or in flight and no
    /// link is opening or waiting for an acknowledgement, following deliveries and every node's
    /// timers. Returns false if that took more than ten simulated minutes.
    /// Once settled, every send has been delivered, or dropped where a link
    /// gave up.
    pub fn settle(&mut self) -> bool {
        self.settle_within(SETTLE_MAX)
    }

    /// As [`SimNet::settle`], giving up after `limit` of simulated time.
    pub fn settle_within(&mut self, limit: Duration) -> bool {
        let deadline = self.clock.now().checked_add(limit);
        loop {
            while self.step() {}
            if self.is_quiet() {
                return true;
            }
            match self.next_event() {
                Some(at) if deadline.is_none_or(|end| at <= end) => self.advance_to(at),
                _ => return false,
            }
        }
    }

    /// Frames each link carried, lost and refused, in the order the
    /// connections were made, each connection's two directions in turn.
    #[must_use]
    pub fn link_stats(&self) -> Vec<LinkStats> {
        self.wires.iter().map(|wire| wire.link.stats()).collect()
    }

    /// No frame in flight, no relayed announce waiting, and no link opening
    /// or waiting for an acknowledgement. After a step a node holds frames
    /// only for a full link, which has frames in flight, so in-flight covers
    /// waiting too. Relays wait on budgets as well, so they are counted.
    fn is_quiet(&self) -> bool {
        let in_flight = self.wires.iter().any(|wire| wire.link.in_flight() > 0)
            || self.airs.iter().any(|shared| !shared.air.is_idle());
        let busy = self.nodes.iter().any(|node| {
            let engine = node.network.backend().engine();
            engine.links_busy() || engine.relays_waiting() > 0
        });
        !in_flight && !busy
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

    /// Opens a fresh interface on `node`, `shared` for a broadcast medium.
    fn open(
        &mut self,
        node: &SimNode,
        bitrate: u64,
        shared: bool,
    ) -> Result<InterfaceId, ConnectError> {
        let count = self
            .interfaces
            .get_mut(node.index)
            .ok_or(ConnectError::Nodes)?;
        *count = count.saturating_add(1);
        let interface = InterfaceId::new(*count);
        let now = self.engine_now();
        let mut engine = node.network.backend().engine();
        let opened = engine.open_interface(interface, bitrate, shared, now);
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
}
