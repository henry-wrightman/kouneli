//! `amid run` (decision register D34): the node, its keys file, and the
//! interfaces the flags name, until the process is stopped.

use std::convert::Infallible;
use std::fmt;
use std::io;
use std::net::SocketAddr;

use ami_core::{InboundConfig, Network};
use ami_iface::{TcpConfig, open_udp};
use ami_node::NodeError;

use crate::Node;
use crate::cli::RunConfig;
use crate::keys::{KeysError, load_or_create};

/// Why the daemon stopped.
#[derive(Debug)]
#[non_exhaustive]
pub enum RunError {
    /// The keys file couldn't be loaded or created.
    Keys(KeysError),
    /// The node couldn't start.
    Node(NodeError),
    /// An interface couldn't be opened at this address.
    Interface(SocketAddr, io::Error),
    /// The node stopped before the interface at this address was added.
    Stopped(SocketAddr),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keys(error) => write!(f, "keys file: {error:?}"),
            Self::Node(error) => write!(f, "node: {error:?}"),
            Self::Interface(addr, error) => write!(f, "{addr}: {error}"),
            Self::Stopped(addr) => write!(f, "{addr}: the node stopped"),
        }
    }
}

/// Runs the node `config` describes on the current Tokio runtime. It runs
/// until the process is stopped, so it returns only an error.
///
/// # Errors
///
/// A [`RunError`] if the keys, the node or an interface can't be set up.
pub async fn run(config: RunConfig) -> Result<Infallible, RunError> {
    let node = start(&config).await?;
    log(&format!("running as {:?}", node.network().local_identity()));
    std::future::pending().await
}

/// Starts the node and opens every interface `config` names.
///
/// # Errors
///
/// As [`run`].
pub async fn start(config: &RunConfig) -> Result<Node, RunError> {
    let keys = load_or_create(&config.data).map_err(RunError::Keys)?;
    let node = Node::start(keys, InboundConfig::default()).map_err(RunError::Node)?;
    for aspect in &config.aspects {
        let destination = node.register(aspect);
        log(&format!("{aspect} is {destination:?}"));
    }
    for addr in &config.listen {
        let bound = node
            .listen(*addr, TcpConfig::default())
            .await
            .map_err(|error| RunError::Interface(*addr, error))?;
        log(&format!("listening on {bound}"));
    }
    for addr in &config.connect {
        node.dial(*addr, TcpConfig::default());
        log(&format!("dialling {addr}"));
    }
    for (bind, broadcast) in &config.udp {
        let interface = open_udp(node.interface_id(), *bind, *broadcast)
            .await
            .map_err(|error| RunError::Interface(*bind, error))?;
        add(&node, interface)
            .await
            .map_err(|()| RunError::Stopped(*bind))?;
        log(&format!("UDP on {bind} to {broadcast}"));
    }
    Ok(node)
}

/// Adds `interface`, letting the driver make room when too many are
/// waiting. Fails only if the node has stopped.
async fn add(node: &Node, mut interface: ami_iface::Interface) -> Result<(), ()> {
    loop {
        match node.add_interface(interface) {
            Ok(()) => return Ok(()),
            Err(_) if node.is_stopped() => return Err(()),
            Err(back) => interface = back,
        }
        tokio::task::yield_now().await;
    }
}

/// One line to standard error, until `tracing` is approved (D34).
fn log(line: &str) {
    eprintln!("amid: {line}");
}
