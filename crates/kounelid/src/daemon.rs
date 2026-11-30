//! `kounelid run` (decision register D34, D111, D116): the node, its keys file,
//! and the interfaces the flags name, the browser gateway among them, until
//! the process is stopped.

use std::fmt;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use kouneli_core::Network;
use kouneli_iface::kiss::{Kiss, KissConfig};
use kouneli_iface::radio::Identification;
use kouneli_iface::rnode::{ConfigError, Rnode};
use kouneli_iface::{TcpConfig, open_udp};
use kouneli_node::NodeError;
use kouneli_runner::emission::{EmissionError, EmissionStore};
use kouneli_runner::keys::{KeysError, load_or_create};
use kouneli_runner::{KissOpenError, KissPort};
use kouneli_runner::{Node, NodeOptions};
use kouneli_ws::listen_ws;

use crate::cli::RunConfig;
use crate::gateway_args::Gateway;

/// Why the daemon stopped.
#[derive(Debug)]
#[non_exhaustive]
pub enum RunError {
    /// The keys file couldn't be loaded or created.
    Keys(KeysError),
    /// The emission-time file couldn't be read (D58).
    Emission(EmissionError),
    /// The node couldn't start.
    Node(NodeError),
    /// An interface couldn't be opened at this address.
    Interface(SocketAddr, io::Error),
    /// The node stopped before the interface at this address was added.
    Stopped(SocketAddr),
    /// The control socket couldn't be opened, such as because a daemon is
    /// already running in the data directory.
    Control(io::Error),
    /// The RNode's settings were refused (spec §7).
    Radio(ConfigError),
    /// The KISS TNC's settings or port were refused (spec §7, D104).
    Kiss(KissOpenError),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keys(error) => write!(f, "{error}"),
            Self::Emission(error) => write!(f, "{error}"),
            Self::Node(error) => write!(f, "{error}"),
            Self::Interface(addr, error) => write!(f, "{addr}: {error}"),
            Self::Stopped(addr) => write!(f, "{addr}: the node stopped"),
            Self::Control(error) => write!(f, "control socket: {error}"),
            Self::Radio(error) => write!(f, "RNode: {error}"),
            Self::Kiss(error) => write!(f, "KISS: {error}"),
        }
    }
}

/// Runs the node `config` describes on the current Tokio runtime until
/// `stop` completes, then shuts it down and waits for its radios to stop,
/// each identifying the station first if it has transmitted since it last
/// did (spec §7, D111).
///
/// # Errors
///
/// A [`RunError`] if the keys, the node or an interface can't be set up.
pub async fn run(config: RunConfig, stop: impl Future<Output = ()>) -> Result<(), RunError> {
    let node = start(&config).await?;
    log(&format!("running as {:?}", node.network().local_identity()));
    stop.await;
    log("stopping");
    node.shutdown();
    if node.radios_running() > 0 {
        log(
            "waiting for the radios to stop, identifying the station if they owe it; \
             stop again to quit at once",
        );
    }
    node.radios_stopped().await;
    log("stopped");
    Ok(())
}

/// Starts the node and opens every interface `config` names.
///
/// # Errors
///
/// As [`run`].
pub async fn start(config: &RunConfig) -> Result<Node, RunError> {
    let rnode = check_radios(config)?;
    let keys = load_or_create(&config.data).map_err(RunError::Keys)?;
    let options = NodeOptions::default()
        .transport(config.transport)
        .prove_deliveries(!config.skip_proofs)
        .open_links(!config.skip_links)
        .kouneli_mode(config.kouneli_mode);
    let options = config
        .interfaces
        .map_or(options, |count| options.max_interfaces(usize::from(count)));
    let store = EmissionStore::open(&config.data).map_err(RunError::Emission)?;
    let node =
        Node::start_with(keys, config.inbound.clone(), options, store).map_err(RunError::Node)?;
    if config.transport {
        log("relaying and forwarding for other nodes");
    }
    if config.skip_proofs {
        log("not proving deliveries");
    }
    if config.skip_links {
        log("not opening links");
    }
    if config.kouneli_mode {
        log("offering Kouneli mode: groups");
    }
    crate::control::serve(&config.data, &node).map_err(RunError::Control)?;
    for aspect in &config.aspects {
        let destination = node.register(aspect);
        log(&format!("{aspect} is {destination:?}"));
    }
    open_interfaces(&node, config, rnode).await?;
    Ok(node)
}

/// Checks the radios' settings before anything opens, so refused settings
/// start nothing, and returns the RNode to open, if any.
fn check_radios(config: &RunConfig) -> Result<Option<(PathBuf, Rnode)>, RunError> {
    if let Some((port, settings)) = config.kiss.as_deref() {
        port.check().map_err(RunError::Kiss)?;
        Kiss::new(*settings, port.link())
            .map_err(|error| RunError::Kiss(KissOpenError::Refused(error)))?;
    }
    config
        .rnode
        .as_deref()
        .map(|(port, settings)| Rnode::new(*settings).map(|rnode| (port.clone(), rnode)))
        .transpose()
        .map_err(RunError::Radio)
}

/// Opens every interface `config` names on `node`, and `rnode` if any.
async fn open_interfaces(
    node: &Node,
    config: &RunConfig,
    rnode: Option<(PathBuf, Rnode)>,
) -> Result<(), RunError> {
    for addr in &config.listen {
        let bound = node
            .listen(*addr, (*config.listen_config).clone())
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
        add(node, interface)
            .await
            .map_err(|()| RunError::Stopped(*bind))?;
        log(&format!("UDP on {bind} to {broadcast}"));
    }
    if let Some(gateway) = config.gateway.as_deref() {
        open_gateway(node, gateway).await?;
    }
    if let Some((port, rnode)) = rnode {
        log_rnode(&port, &rnode);
        // ADR 0005: the radio stays off until hardware confirms the device.
        node.open_rnode_at(rnode, port);
    }
    if let Some((port, settings)) = config.kiss.as_deref() {
        log_kiss(port, settings);
        node.open_kiss(*settings, port.clone())
            .map_err(RunError::Kiss)?;
    }
    Ok(())
}

/// Listens for browsers at the gateway's address, and only there (D12),
/// handing the node each connection (ADR 0014, D116).
async fn open_gateway(node: &Node, gateway: &Gateway) -> Result<(), RunError> {
    let refused = |error| RunError::Interface(gateway.addr, error);
    let origins = gateway.origins.clone();
    let acceptor = listen_ws(gateway.addr, origins, gateway.config)
        .await
        .map_err(refused)?;
    let bound = acceptor.local_addr().map_err(refused)?;
    let acceptor = Arc::new(acceptor);
    node.accept_from(move |id| {
        let acceptor = Arc::clone(&acceptor);
        async move { acceptor.accept(id).await }
    });
    log(&format!(
        "browser gateway on {bound}, at most {} connections; \
         TLS is the web server's in front of it",
        gateway.config.max_connections
    ));
    Ok(())
}

/// The callsign a radio identifies with, if any (spec §7, D111).
fn log_identification(identification: Option<Identification>) {
    if let Some(identification) = identification {
        log(&format!(
            "identifying as {} before transmitting, every {} min while transmitting, \
             and when stopping after transmitting",
            identification.callsign(),
            identification.interval().as_secs() / 60,
        ));
    }
}

/// The KISS TNC's settings as the region took them (D104).
fn log_kiss(port: &KissPort, config: &KissConfig) {
    let at = match port {
        KissPort::Serial { path, baud } => format!("{} at {baud} baud", path.display()),
        KissPort::Tcp(addr) => format!("{addr}"),
    };
    log(&format!(
        "KISS TNC on {at}: {:?} at {} Hz, {} Hz wide, {} bit/s, {} dBm declared, flow control {}; \
         nothing transmitted until the regulations are settled",
        config.region,
        config.channel.frequency_hz,
        config.channel.width_hz,
        config.bits_per_second,
        config.tx_power_dbm,
        if config.flow_control { "on" } else { "off" },
    ));
    log_identification(config.identification);
    if let KissPort::Serial { path, .. } = port
        && !path.exists()
    {
        log(&format!(
            "{} doesn't exist yet; trying again until it does",
            path.display()
        ));
    }
}

/// Adds `interface`, letting the driver make room when too many are
/// waiting. Fails only if the node has stopped.
async fn add(node: &Node, mut interface: kouneli_iface::Interface) -> Result<(), ()> {
    loop {
        match node.add_interface(interface) {
            Ok(()) => return Ok(()),
            Err(_) if node.is_stopped() => return Err(()),
            Err(back) => interface = back,
        }
        tokio::task::yield_now().await;
    }
}

/// The RNode's settings as the region took them, and a warning if its port
/// isn't there yet: opening it again is silent (D67).
fn log_rnode(port: &std::path::Path, rnode: &Rnode) {
    let config = rnode.config();
    let encryption = config.rules().is_ok_and(|rules| rules.encryption);
    log(&format!(
        "RNode on {}: {:?} at {} Hz, {} Hz wide, SF{}, CR 4/{}, {} dBm{}; radio off",
        port.display(),
        config.region,
        config.channel.frequency_hz,
        config.channel.bandwidth.hz(),
        config.spreading_factor.get(),
        config.coding_rate.denominator(),
        config.tx_power_dbm,
        if encryption {
            ""
        } else {
            ", nothing encrypted"
        },
    ));
    log_identification(config.identification);
    if !port.exists() {
        log(&format!(
            "{} doesn't exist yet; trying again until it does",
            port.display()
        ));
    }
}

/// One line to standard error, until `tracing` is approved (D34).
/// Writes `line` to stderr, ignoring a closed one, as a pipe to a reader the
/// same Ctrl-C stopped is, so stopping goes on (D111).
fn log(line: &str) {
    let _ = writeln!(io::stderr(), "kounelid: {line}");
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kouneli_core::InboundConfig;
    use kouneli_iface::open_udp;
    use kouneli_node::IdentityKeys;

    use super::{RunError, add};
    use kouneli_runner::Node;
    use kouneli_runner::emission::{EmissionError, EmissionStore};
    use kouneli_runner::keys::KeysError;

    #[test]
    fn adding_to_a_stopped_node_gives_up() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("kounelid-stopped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let store = EmissionStore::open(&dir).unwrap();
        runtime.block_on(async {
            let keys = IdentityKeys::generate().unwrap();
            let node = Node::start(keys, InboundConfig::default(), store).unwrap();
            node.shutdown();
            assert!(node.is_stopped());
            let any = "127.0.0.1:0".parse().unwrap();
            let udp = open_udp(node.interface_id(), any, any).await.unwrap();
            let added = tokio::time::timeout(Duration::from_secs(1), add(&node, udp)).await;
            assert_eq!(added, Ok(Err(())));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_name_what_failed() {
        let addr = "127.0.0.1:1".parse().unwrap();
        let cases = [
            (
                RunError::Keys(KeysError::DirectoryExposed),
                "someone else can write to the data directory",
            ),
            (
                RunError::Emission(EmissionError::Malformed),
                "the emission-time file doesn't hold a valid time",
            ),
            (
                RunError::Node(kouneli_node::NodeError::Config),
                "the routing settings are out of range",
            ),
            (
                RunError::Interface(addr, std::io::ErrorKind::AddrInUse.into()),
                "127.0.0.1:1: address in use",
            ),
            (RunError::Stopped(addr), "127.0.0.1:1: the node stopped"),
        ];
        for (error, text) in cases {
            assert_eq!(error.to_string(), text);
        }
    }
}
