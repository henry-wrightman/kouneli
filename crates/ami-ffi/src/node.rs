//! Running a node from Kotlin (ADR 0006): `AmiNode`, outside spec §12. The
//! node runs on a thread of its own (`ami_runner::NodeThread`), so no Tokio
//! type or feature reaches the bindings.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ami_core::InboundConfig;
use ami_iface::TcpConfig;
use ami_runner::emission::EmissionStore;
use ami_runner::{NodeOptions, NodeThread, keys};

use crate::bluetooth::AmiBluetoothLink;
use crate::network::AmiNetwork;
use crate::types::{self, AmiError};

/// How a node runs. The defaults match `ami_runner::NodeOptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AmiOptions {
    /// Relay announces and forward packets for other nodes.
    #[uniffi(default = false)]
    pub transport: bool,
    /// Prove each single packet handed to a stream.
    #[uniffi(default = true)]
    pub prove_deliveries: bool,
    /// How long to wait for a single packet's proof once it has been sent,
    /// in milliseconds.
    #[uniffi(default = 10000)]
    pub proof_wait_ms: u64,
    /// Messages each inbound stream holds, if fewer than the default (spec
    /// §12). Larger values are held to the default.
    #[uniffi(default = None)]
    pub inbound_capacity: Option<u32>,
    /// Open a link to a destination on the first send to it. Off, every
    /// message is a single packet settled by the recipient's proof.
    #[uniffi(default = true)]
    pub open_links: bool,
    /// Offer Ami mode's *groups*: exchange group keys with members that
    /// offer it too, and send a group on LoRa as one packet where it can
    /// (ADR 0016). Off by default.
    #[uniffi(default = false)]
    pub ami_mode: bool,
}

/// What a node is doing, for status screens and tests: its interfaces, the
/// frames it has sent and received, and whether it is idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AmiNodeStatus {
    pub interfaces: u32,
    /// Links open or opening.
    pub links: u32,
    pub frames_sent: u64,
    pub frames_received: u64,
    /// Sent messages whose delivery proofs have arrived.
    pub deliveries_proven: u64,
    /// Nothing waiting to be sent, and no link waiting on an acknowledgement.
    pub idle: bool,
    /// Whether the node offers Ami mode.
    #[uniffi(default = false)]
    pub ami_mode: bool,
}

/// A running node. Dropping the last reference shuts it down.
#[derive(uniffi::Object)]
pub struct AmiNode(NodeThread);

#[uniffi::export]
impl AmiNode {
    /// Starts a node with the keys and emission-time file in `data_dir`,
    /// usually the app's private files directory. The keys are created on
    /// first use and never leave the directory (D10).
    ///
    /// # Errors
    ///
    /// [`AmiError::DataDirectory`] if the directory or its files fail their
    /// checks, and [`AmiError::Io`] if the node's thread can't start.
    #[uniffi::constructor]
    pub fn start(data_dir: &str, options: AmiOptions) -> Result<Arc<Self>, AmiError> {
        let dir = Path::new(data_dir);
        let directory = |reason: String| AmiError::DataDirectory { reason };
        let keys = keys::load_or_create(dir).map_err(|e| directory(e.to_string()))?;
        let store = EmissionStore::open(dir).map_err(|e| directory(e.to_string()))?;
        let capacity = options.inbound_capacity;
        let options = NodeOptions::default()
            .transport(options.transport)
            .prove_deliveries(options.prove_deliveries)
            .proof_wait(Duration::from_millis(options.proof_wait_ms))
            .open_links(options.open_links)
            .ami_mode(options.ami_mode);
        let inbound = inbound(capacity);
        let node = NodeThread::start(keys, inbound, options, store).map_err(io)?;
        Ok(Arc::new(Self(node)))
    }

    /// The section 12 API.
    pub fn network(&self) -> Arc<AmiNetwork> {
        Arc::new(AmiNetwork(self.0.network()))
    }

    /// The node's destination for `aspect`, which it starts accepting and
    /// announcing: 16 bytes. Subscribe first so nothing is missed.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `aspect` isn't a valid name.
    pub fn register(&self, aspect: &str) -> Result<Vec<u8>, AmiError> {
        let aspect = types::aspect(aspect)?;
        Ok(self.0.register(&aspect).as_bytes().to_vec())
    }

    /// Listens for TCP connections on `addr`, such as `"0.0.0.0:4242"`, and
    /// returns the address bound.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] for a malformed address, and
    /// [`AmiError::Io`] if binding fails or the node has stopped.
    pub async fn listen(&self, addr: &str) -> Result<String, AmiError> {
        let addr = address(addr)?;
        let bound = self.0.listen(addr, TcpConfig::default()).await;
        bound.map(|bound| bound.to_string()).map_err(io)
    }

    /// Dials `addr` over TCP, and dials again whenever the connection
    /// closes.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] for a malformed address.
    pub fn dial(&self, addr: &str) -> Result<(), AmiError> {
        self.0.dial(address(addr)?, TcpConfig::default());
        Ok(())
    }

    /// Opens a UDP interface bound to `bind` that sends to `broadcast`.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] for a malformed address, and
    /// [`AmiError::Io`] if binding fails or the node has stopped.
    pub async fn open_udp(&self, bind: &str, broadcast: &str) -> Result<(), AmiError> {
        let (bind, broadcast) = (address(bind)?, address(broadcast)?);
        self.0.open_udp(bind, broadcast).await.map_err(io)
    }

    /// A link for one new Bluetooth LE connection, which Kotlin feeds with
    /// what the peer sends and drains for what to write (ADR 0007).
    ///
    /// # Errors
    ///
    /// [`AmiError::Io`] once the node has stopped or eight links are open.
    pub fn open_bluetooth(&self) -> Result<Arc<AmiBluetoothLink>, AmiError> {
        let link = self.0.open_bluetooth().map_err(io)?;
        Ok(Arc::new(AmiBluetoothLink(link)))
    }

    /// Starts or stops relaying for other nodes, without restarting: on
    /// while the phone charges, off on battery (spec §14). Starts as
    /// [`AmiOptions::transport`] says.
    pub fn set_relaying(&self, on: bool) {
        self.0.set_transport(on);
    }

    /// Whether the node relays for other nodes.
    pub fn is_relaying(&self) -> bool {
        self.0.is_transport()
    }

    /// Whether the node knows a path to `destination`, 16 bytes.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `destination` isn't 16 bytes.
    pub fn knows_path(&self, destination: Vec<u8>) -> Result<bool, AmiError> {
        let to = types::destination(&destination)
            .ok_or_else(|| AmiError::invalid("a destination is 16 bytes"))?;
        Ok(self.0.knows_path(&to))
    }

    /// What the node is doing now.
    pub fn status(&self) -> AmiNodeStatus {
        let (frames_sent, frames_received) = self.0.traffic();
        AmiNodeStatus {
            interfaces: u32::try_from(self.0.interfaces()).unwrap_or(u32::MAX),
            links: u32::try_from(self.0.links()).unwrap_or(u32::MAX),
            frames_sent,
            frames_received,
            deliveries_proven: self.0.deliveries_proven(),
            idle: self.0.is_idle(),
            ami_mode: self.0.offers_ami_mode(),
        }
    }

    /// Whether the node has stopped.
    pub fn is_stopped(&self) -> bool {
        self.0.is_stopped()
    }

    /// Stops the node: sends are refused, streams yield what they hold and
    /// end, and every interface closes.
    pub fn shutdown(&self) {
        self.0.shutdown();
    }
}

/// Streams of `capacity` messages each, or the default.
fn inbound(capacity: Option<u32>) -> InboundConfig {
    let default = InboundConfig::default();
    capacity.map_or(default.clone(), |capacity| {
        let capacity = usize::try_from(capacity).unwrap_or(usize::MAX);
        InboundConfig::new(capacity, default.total_bytes())
    })
}

fn address(addr: &str) -> Result<SocketAddr, AmiError> {
    addr.parse().map_err(AmiError::invalid)
}

fn io(error: std::io::Error) -> AmiError {
    AmiError::Io {
        reason: error.to_string(),
    }
}
